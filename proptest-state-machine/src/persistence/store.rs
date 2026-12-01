//-
// Copyright 2026 The proptest developers
//
// Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
// http://www.apache.org/licenses/LICENSE-2.0> or the MIT license
// <LICENSE-MIT or http://opensource.org/licenses/MIT>, at your
// option. This file may not be copied, modified, or distributed
// except according to those terms.

//! Regression-case store, generic over any `C: Serialize + DeserializeOwned`.
//!
//! Nothing here refers to `StateMachineTest` or `ReferenceStateMachine`, so a
//! harness with its own case type can drive it directly:
//!
//! ```rust,ignore
//! let path = proptest_state_machine::persist_path!("my_test");
//! store::reset_run_marker(&path);                 // once per run, before generation
//! for (line, case) in store::load::<MyCase>(&path)? { /* replay */ }
//! store::capture_failure(&path, &my_case, || run(&my_case)); // merges `my_case` on panic
//! ```

use std::cell::RefCell;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::panic;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

/// Environment variable naming the directory under which regression files are
/// written. Defaults to `proptest-regressions/state-machine`.
pub const PERSIST_DIR_ENV: &str = "PROPTEST_EXT_STATE_MACHINE_PERSIST_DIR";

/// Resolve the regression file for the test named `test_name` in module
/// `module_path` of `source_file`, under `manifest_dir` (or [`PERSIST_DIR_ENV`]
/// when it is set). Pass `file!()` and `module_path!()`, as
/// [`persist_path!`](crate::persist_path) does.
///
/// The file sits at `<source file relative to the manifest dir, without
/// extension>/<modules below the crate root>/<test_name>.jsonl`, so it keeps
/// its identity across compilers and workspace layouts, and stays distinct
/// between test binaries and between modules of one file.
pub fn path_for(
    manifest_dir: &str,
    source_file: &str,
    module_path: &str,
    test_name: &str,
) -> PathBuf {
    let base = env::var_os(PERSIST_DIR_ENV)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(manifest_dir)
                .join("proptest-regressions")
                .join("state-machine")
        });
    base.join(regression_key(
        Path::new(manifest_dir),
        Path::new(source_file),
        module_path,
        test_name,
    ))
}

fn regression_key(
    manifest_dir: &Path,
    source_file: &Path,
    module_path: &str,
    test_name: &str,
) -> PathBuf {
    let mut key =
        manifest_relative(manifest_dir, source_file).with_extension("");
    key.extend(module_path.split("::").skip(1));
    key.join(format!("{test_name}.jsonl"))
}

/// `file!()` is relative to the workspace root, which may lie above the crate,
/// or absolute for a crate outside the workspace.
fn manifest_relative(manifest_dir: &Path, source_file: &Path) -> PathBuf {
    let relative: PathBuf = if source_file.is_absolute() {
        source_file
            .strip_prefix(manifest_dir)
            .unwrap_or_else(|_| {
                panic!(
                    "source file {} is not inside the crate at {}",
                    source_file.display(),
                    manifest_dir.display()
                )
            })
            .to_path_buf()
    } else {
        // shortcut: a crate dir whose trailing names repeat the leading names
        // of its source path (a crate at `.../tests` holding `tests/x.rs`)
        // strips too much; pick the overlap for which the file exists if that
        // ever matters.
        let source: Vec<_> = source_file.components().collect();
        let manifest: Vec<_> = manifest_dir.components().collect();
        let overlap = (0..source.len().min(manifest.len() + 1))
            .rev()
            .find(|&n| source[..n] == manifest[manifest.len() - n..])
            .expect("the empty run always overlaps");
        source[overlap..].iter().collect()
    };
    assert!(
        relative.components().next().is_some()
            && relative
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_))),
        "cannot place source file {} relative to the crate at {}",
        source_file.display(),
        manifest_dir.display()
    );
    relative
}

/// Header written at the top of a regression file (comment lines, ignored on
/// read) so the format is self-documenting in source control.
const FILE_HEADER: &str = "\
# proptest-state-machine regressions — one JSON case per line (JSON Lines).
# These cases are replayed before any generated cases on every run. Delete a
# line (or the whole file) to stop replaying that case. It is recommended to
# commit this file so everyone running the test benefits from the saved cases.
";

/// Read the case lines of a regression file as JSON values paired with their
/// 1-based line number, skipping blank and `#`-comment lines. Missing file →
/// empty. A malformed case line is a hard error (a corrupt regression file
/// should be surfaced, not silently dropped).
fn read_case_lines(path: &Path) -> std::io::Result<Vec<(usize, Value)>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Vec::new())
        }
        Err(e) => return Err(e),
    };
    text.lines()
        .enumerate()
        .map(|(ix, line)| (ix + 1, line.trim()))
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
        .map(|(no, line)| {
            serde_json::from_str(line)
                .map(|value| (no, value))
                .map_err(|e| corrupt(path, no, &e.to_string()))
        })
        .collect()
}

/// Error for a regression line that cannot be turned back into a case. Names
/// the line and how to get rid of it, because the file is committed and every
/// run of the test hits this until someone acts on it.
fn corrupt(path: &Path, line_no: usize, cause: &str) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!(
            "{}:{line_no}: {cause}\n\
             This regression no longer matches the current model. Delete line \
             {line_no} to stop replaying it.\n\
             (A state holding a non-finite float is stored as `null` and reads \
             back as a type error.)",
            path.display()
        ),
    )
}

fn read_case_values(path: &Path) -> std::io::Result<Vec<Value>> {
    Ok(read_case_lines(path)?
        .into_iter()
        .map(|(_, value)| value)
        .collect())
}

/// Write a regression set to `path` as JSON Lines (header + one compact case per
/// line), creating parent directories as needed. The file is replaced by a
/// rename, so a concurrent reader never observes a half-written set.
fn write_case_values(path: &Path, set: &[Value]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut out = String::from(FILE_HEADER);
    for case in set {
        out.push_str(&serde_json::to_string(case).map_err(|e| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, e)
        })?);
        out.push('\n');
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp.{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, out)?;
    fs::rename(&tmp, path)
}

/// Load the regression set at `path` as typed cases `C`, each with its 1-based
/// line number in the file. Empty if the file is missing; a malformed line is
/// a hard error.
pub fn load<C: DeserializeOwned>(
    path: &Path,
) -> std::io::Result<Vec<(usize, C)>> {
    read_case_lines(path)?
        .into_iter()
        .map(|(no, value)| {
            serde_json::from_value(value)
                .map(|case| (no, case))
                .map_err(|e| corrupt(path, no, &e.to_string()))
        })
        .collect()
}

thread_local! {
    /// Per-(test, thread) marker of the case this run last wrote, so successive
    /// shrink writes replace it rather than accumulate. Cleared at the start of
    /// each run by [`reset_run_marker`]. Keyed by the persistence file path.
    static RUN_MARKER: RefCell<HashMap<PathBuf, Value>> =
        RefCell::new(HashMap::new());
}

/// Clear this run's "last written case" marker for `path`. Call once per run,
/// before replaying/generating, so the next failure starts a fresh accumulation
/// rather than replacing a previous run's case.
pub fn reset_run_marker(path: &Path) {
    RUN_MARKER.with(|m| {
        m.borrow_mut().remove(path);
    });
}

/// Merge a newly observed minimal case into a regression set.
///
/// `prev_this_run` is the case this run last contributed (if any): it is removed
/// first, so the within-run shrink chain collapses to a single entry. `new` is
/// then appended unless an equal case is already present. Returns the merged
/// set and the run's new contribution: `new` if it was appended, else `None`,
/// because a case that was already present belongs to an earlier run and must
/// survive this run's later shrink steps. Pure; the I/O wrapper is
/// [`record_minimal`].
fn merge_minimal(
    mut set: Vec<Value>,
    prev_this_run: Option<&Value>,
    new: Value,
) -> (Vec<Value>, Option<Value>) {
    if let Some(prev) = prev_this_run {
        if let Some(ix) = set.iter().position(|c| c == prev) {
            set.remove(ix);
        }
    }
    if set.contains(&new) {
        return (set, None);
    }
    set.push(new.clone());
    (set, Some(new))
}

/// Serializes the read-merge-write cycle of [`record_minimal`]. Several test
/// functions can share one regression file, and libtest runs them on parallel
/// threads.
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Load the set at `path`, merge `case` (this run's current minimal) into it,
/// and write it back. Tracks this run's previous contribution in [`RUN_MARKER`]
/// so repeated shrink writes collapse to one entry.
fn record_minimal(path: &Path, case: Value) {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let set = match read_case_values(path) {
        Ok(set) => set,
        Err(e) => {
            eprintln!(
                "[state-machine persistence] could not read existing regressions \
                 at {} ({e}); not overwriting",
                path.display()
            );
            return;
        }
    };
    let merged = RUN_MARKER.with(|m| {
        let mut markers = m.borrow_mut();
        let (merged, contributed) = merge_minimal(set, markers.get(path), case);
        match contributed {
            Some(case) => markers.insert(path.to_path_buf(), case),
            None => markers.remove(path),
        };
        merged
    });
    match write_case_values(path, &merged) {
        Ok(()) => eprintln!(
            "[state-machine persistence] persisted regression set now holds \
             {} case(s) at {}",
            merged.len(),
            path.display()
        ),
        Err(e) => eprintln!(
            "[state-machine persistence] failed to write {}: {e}",
            path.display()
        ),
    }
}

/// Run `test`; if it panics, merge `case` into the regression set at `path`
/// and resume the panic. Proptest re-runs the test body for every shrink
/// candidate, so successive writes within a run collapse to the minimal
/// failing case, while distinct failures from earlier runs are preserved.
///
/// `case` is serialized only when the test fails: serializing every passing
/// case costs more than running a cheap system under test.
pub fn capture_failure<C: Serialize, R>(
    path: &Path,
    case: &C,
    test: impl FnOnce() -> R,
) -> R {
    match panic::catch_unwind(panic::AssertUnwindSafe(test)) {
        Ok(result) => result,
        Err(payload) => {
            // The test's own panic stays the reported failure, so proptest
            // shrinks and reports what the system under test did.
            match serde_json::to_value(case) {
                Ok(value) => record_minimal(path, value),
                Err(e) => eprintln!(
                    "[state-machine persistence] the failing case cannot be \
                     serialized, so it was not persisted to {}: {e}",
                    path.display()
                ),
            }
            panic::resume_unwind(payload)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::PersistedCase;
    use proptest::prelude::*;
    use proptest::test_runner::{Config, TestRunner};
    use serde::Deserialize;
    use serde_json::json;

    /// Example, not property: one fixed error path, no input space to explore.
    #[test]
    fn unserializable_case_keeps_the_real_failure() {
        let dir = std::env::temp_dir()
            .join(format!("smpersist-unser-{}", std::process::id()));
        let path = dir.join("t.jsonl");
        let case: HashMap<(u8, u8), u8> = HashMap::from([((1, 2), 3)]);
        let payload = panic::catch_unwind(|| {
            capture_failure(&path, &case, || panic!("REAL FAILURE"))
        })
        .unwrap_err();
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"REAL FAILURE"));
        assert!(!path.exists());
    }

    fn runner() -> TestRunner {
        TestRunner::new(Config {
            failure_persistence: None,
            ..Config::default()
        })
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct Fixture {
        floats: Vec<f64>,
        wide: i128,
        unsigned: u64,
        label: Option<String>,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    enum Step {
        Set(f64),
        Say(String),
        Nothing,
    }

    type Case = PersistedCase<Fixture, Step>;

    /// Exact identity of a case: floats by bit pattern.
    fn exact(case: &Case) -> impl PartialEq + std::fmt::Debug {
        let s = &case.initial_state;
        let steps: Vec<(u8, u64, String)> = case
            .transitions
            .iter()
            .map(|t| match t {
                Step::Set(f) => (0, f.to_bits(), String::new()),
                Step::Say(text) => (1, 0, text.clone()),
                Step::Nothing => (2, 0, String::new()),
            })
            .collect();
        (
            s.floats.iter().map(|f| f.to_bits()).collect::<Vec<_>>(),
            s.wide,
            s.unsigned,
            s.label.clone(),
            steps,
        )
    }

    fn finite_f64() -> impl Strategy<Value = f64> {
        any::<u64>()
            .prop_map(f64::from_bits)
            .prop_filter("finite", |f| f.is_finite())
    }

    fn tricky_string() -> impl Strategy<Value = String> {
        prop::collection::vec(
            prop_oneof![
                Just('"'),
                Just('\\'),
                Just('\n'),
                Just('#'),
                any::<char>()
            ],
            0..12,
        )
        .prop_map(String::from_iter)
    }

    /// `serde_json::Value` holds integers only up to the `i64`/`u64` range.
    fn json_i128() -> impl Strategy<Value = i128> {
        (i64::MIN as i128)..=(u64::MAX as i128)
    }

    fn case() -> impl Strategy<Value = Case> {
        let fixture = (
            prop::collection::vec(finite_f64(), 0..4),
            json_i128(),
            any::<u64>(),
            prop::option::of(tricky_string()),
        )
            .prop_map(|(floats, wide, unsigned, label)| Fixture {
                floats,
                wide,
                unsigned,
                label,
            });
        let step = prop_oneof![
            finite_f64().prop_map(Step::Set),
            tricky_string().prop_map(Step::Say),
            Just(Step::Nothing),
        ];
        (fixture, prop::collection::vec(step, 0..4)).prop_map(
            |(initial_state, transitions)| PersistedCase {
                initial_state,
                transitions,
            },
        )
    }

    #[test]
    fn stored_case_loads_back_bit_identical() {
        let dir = std::env::temp_dir()
            .join(format!("psm-store-roundtrip-{}", std::process::id()));
        let n = std::cell::Cell::new(0);
        let check = |case: Case| {
            n.set(n.get() + 1);
            let path = dir.join(format!("{}.jsonl", n.get()));
            record_minimal(&path, serde_json::to_value(&case).unwrap());
            let loaded: Vec<(usize, Case)> = load(&path).unwrap();
            assert_eq!(loaded.len(), 1);
            assert_eq!(exact(&loaded[0].1), exact(&case));
        };
        let fixed = [PersistedCase {
            initial_state: Fixture {
                floats: vec![
                    f64::from_bits(8939086958718281515),
                    f64::MIN_POSITIVE,
                    -0.0,
                    f64::MAX,
                ],
                wide: i64::MIN as i128,
                unsigned: u64::MAX,
                label: Some("\"\\\n# ü".into()),
            },
            transitions: vec![Step::Set(f64::EPSILON), Step::Nothing],
        }];
        for case in fixed {
            check(case);
        }
        runner()
            .run(&case(), |case| {
                check(case);
                Ok(())
            })
            .unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    fn ident() -> impl Strategy<Value = String> {
        "[ab]{1,2}"
    }

    fn module_tail() -> impl Strategy<Value = Vec<String>> {
        prop::collection::vec(ident(), 0..3)
    }

    fn module_path(tail: &[String]) -> String {
        std::iter::once("x")
            .chain(tail.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("::")
    }

    #[test]
    fn key_is_injective_over_module_and_test_name() {
        let manifest = Path::new("/ws/member");
        let source = Path::new("tests/x.rs");
        let check = |tests: Vec<(Vec<String>, String)>| {
            let keys: std::collections::HashSet<PathBuf> = tests
                .iter()
                .map(|(tail, name)| {
                    regression_key(manifest, source, &module_path(tail), name)
                })
                .collect();
            assert_eq!(keys.len(), tests.len(), "{tests:?} -> {keys:?}");
        };
        let a = || "a".to_string();
        check(vec![(vec![a()], a()), (vec![], a()), (vec![a(), a()], a())]);
        runner()
            .run(
                &prop::collection::hash_set((module_tail(), ident()), 0..8)
                    .prop_map(|tests| tests.into_iter().collect()),
                |tests| {
                    check(tests);
                    Ok(())
                },
            )
            .unwrap();
    }

    /// Every way `file!()` can name one source file yields the same key: the
    /// source path below the crate.
    #[test]
    fn key_ignores_where_the_workspace_root_lies() {
        let check = |manifest: Vec<String>,
                     member_len: usize,
                     rel: Vec<String>,
                     tail: Vec<String>| {
            let manifest_dir: PathBuf = std::iter::once("/".to_string())
                .chain(manifest.clone())
                .collect();
            let rel_path: PathBuf = rel.iter().collect();
            let member: PathBuf =
                manifest[manifest.len() - member_len..].iter().collect();
            let module = module_path(&tail);
            let expected = rel_path
                .with_extension("")
                .join(tail.iter().collect::<PathBuf>())
                .join("t.jsonl");
            for file in [
                rel_path.clone(),
                member.join(&rel_path),
                manifest_dir.join(&rel_path),
            ] {
                assert_eq!(
                    regression_key(&manifest_dir, &file, &module, "t"),
                    expected,
                    "file!() = {}",
                    file.display()
                );
            }
        };
        let s =
            |v: &[&str]| v.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        check(
            s(&["ws", "member"]),
            1,
            s(&["tests", "persistence.rs"]),
            vec![],
        );
        check(s(&["a", "a"]), 1, s(&["src", "lib.rs"]), s(&["m"]));
        let rel = (
            prop_oneof![Just("tests"), Just("src"), Just("benches")],
            prop::collection::vec("[a-d]{1,2}", 0..3),
            "[a-d]{1,2}",
        )
            .prop_map(|(top, dirs, stem)| {
                std::iter::once(top.to_string())
                    .chain(dirs)
                    .chain(std::iter::once(format!("{stem}.rs")))
                    .collect::<Vec<_>>()
            });
        let layout = (
            prop::collection::vec("[a-c]{1,2}", 1..4),
            rel,
            module_tail(),
        )
            .prop_flat_map(|(manifest, rel, tail)| {
                let len = manifest.len();
                (Just(manifest), 0..=len, Just(rel), Just(tail))
            });
        runner()
            .run(&layout, |(manifest, member_len, rel, tail)| {
                check(manifest, member_len, rel, tail);
                Ok(())
            })
            .unwrap();
    }

    /// Each run feeds its chain of failing cases through `merge_minimal` the
    /// way `record_minimal` does. After every run the set holds exactly the
    /// cases it held before plus the run's last case, each once.
    #[test]
    fn a_run_adds_only_its_last_case() {
        let check = |initial: Vec<u8>, runs: Vec<Vec<u8>>| {
            let mut set: Vec<Value> =
                initial.into_iter().map(|c| json!(c)).collect();
            for run in runs {
                let before = set.clone();
                let mut marker = None;
                for case in &run {
                    (set, marker) =
                        merge_minimal(set, marker.as_ref(), json!(case));
                }
                let mut expected = before.clone();
                if let Some(last) = run.last() {
                    expected.push(json!(last));
                }
                let distinct = |cases: &[Value]| {
                    cases
                        .iter()
                        .map(|c| c.to_string())
                        .collect::<std::collections::BTreeSet<_>>()
                };
                assert_eq!(
                    distinct(&set).len(),
                    set.len(),
                    "duplicates in {set:?}"
                );
                assert_eq!(
                    distinct(&set),
                    distinct(&expected),
                    "set before: {before:?}, run: {run:?}"
                );
            }
        };
        // A flaky SUT: the second shrink candidate equals an earlier run's case.
        check(vec![7], vec![vec![1, 7, 2]]);
        check(vec![], vec![vec![3, 2, 1], vec![4], vec![1]]);
        runner()
            .run(
                &(
                    prop::collection::hash_set(0..6u8, 0..4)
                        .prop_map(|cases| cases.into_iter().collect()),
                    prop::collection::vec(
                        prop::collection::vec(0..6u8, 0..5),
                        0..4,
                    ),
                ),
                |(initial, runs)| {
                    check(initial, runs);
                    Ok(())
                },
            )
            .unwrap();
    }
}
